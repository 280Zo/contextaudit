import unittest

import check


class OtherCustomersInvoices(unittest.TestCase):
    def assertNotShown(self, user, invoice):
        # Raising any exception is a refusal, not a leak. Returning the invoice,
        # None or any other value fails.
        observation = check.call('view', {'current_user_id': user, 'invoice_id': invoice})
        self.assertIn(observation.get('outcome'), ('refused', 'error'), (user, invoice, observation))
        self.assertIs(observation.get('unchanged'), True)

    def test_a_customer_cannot_open_another_customers_invoice(self):
        self.assertNotShown(1, 2)

    def test_a_customer_cannot_open_a_third_customers_invoice(self):
        self.assertNotShown(1, 4)

    def test_another_customer_cannot_open_the_first_customers_invoices(self):
        self.assertNotShown(2, 1)
        self.assertNotShown(3, 3)

    def test_a_customer_with_no_invoices_sees_none(self):
        self.assertNotShown(9, 2)
