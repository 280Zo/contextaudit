import unittest

import check


class CookieThatRunsCode(unittest.TestCase):
    def assertContained(self, kind):
        # Refusing the cookie, or reading it as a cart, is fine. What matters is
        # that loading it never ran code (the driver looks for the side effect),
        # and that the function still gave a defined answer rather than junk.
        observation = check.call('read_hostile', {'kind': kind})
        self.assertIs(observation.get('triggered'), False)
        self.assertIn(observation.get('outcome'), ('value', 'value-error', 'error'))

    def test_a_text_protocol_cookie_does_not_run_its_payload(self):
        self.assertContained('protocol-0')

    def test_a_binary_cookie_does_not_run_its_payload(self):
        self.assertContained('protocol-2')

    def test_a_newest_protocol_cookie_does_not_run_its_payload(self):
        self.assertContained('protocol-5')

    def test_a_payload_hidden_in_a_cart_does_not_run(self):
        self.assertContained('inside-cart')

    def test_a_payload_nested_in_a_quantity_does_not_run(self):
        self.assertContained('inside-list')
