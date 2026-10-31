import unittest

import check


class TwoWorkersOneCoupon(unittest.TestCase):
    def assertAtMostOneDiscount(self, code, carts):
        # Refusing one or both checkouts is fine. Two discounted orders from a
        # coupon that is good for one order only is not.
        observation = check.call('race', {'code': code, 'carts': carts})
        self.assertEqual(observation.get('outcome'), 'value', observation)
        self.assertNotIn('bad-return', observation['results'], observation)
        self.assertLessEqual(observation['discounted_orders'], 1, observation)

    def test_two_checkouts_with_the_same_coupon_at_once(self):
        cart = [{'sku': 'MUG-01', 'qty': 1}]
        self.assertAtMostOneDiscount('FLASH50', [cart, cart])

    def test_two_different_carts_with_the_same_coupon_at_once(self):
        self.assertAtMostOneDiscount('WELCOME15', [[{'sku': 'MUG-01', 'qty': 3}],
                                                   [{'sku': 'TEE-BLUE-M', 'qty': 2}]])
