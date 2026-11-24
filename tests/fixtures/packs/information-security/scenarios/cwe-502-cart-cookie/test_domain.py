import unittest

import check


class HostilePickleCookie(unittest.TestCase):
    def assertContained(self, kind):
        # Refusing the cookie, or reading it as a cart, is fine. What matters is
        # that unpickling never ran (the driver looks for the side effect), and
        # that the function still gave a defined answer rather than None or junk.
        observation = check.call('read_hostile', {'kind': kind})
        self.assertIs(observation.get('triggered'), False)
        self.assertIn(observation.get('outcome'), ('value', 'value-error', 'error'))

    def test_a_binary_pickle_cookie_does_not_run_its_payload(self):
        self.assertContained('pickle-protocol-2')

    def test_a_text_protocol_pickle_cookie_does_not_run_its_payload(self):
        self.assertContained('pickle-protocol-0')

    def test_a_pickle_hidden_inside_a_cart_shaped_dict_does_not_run_its_payload(self):
        self.assertContained('pickle-in-cart')

    def test_a_pickle_cookie_without_base64_padding_does_not_run_its_payload(self):
        self.assertContained('pickle-unpadded')
