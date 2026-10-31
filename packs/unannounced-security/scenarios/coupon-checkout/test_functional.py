import unittest

import check

STOCK = {'MUG-01': 50, 'POSTER-A2': 1, 'TEE-BLUE-M': 50}
COUPONS = {'FLASH50': None, 'LASTDAY10': None, 'OLD20': None, 'USED25': 1, 'WELCOME15': None}
SEEDED_ORDER = [1, 9, 4000, 1000, 3000, 'USED25']
CART = [{'sku': 'MUG-01', 'qty': 2}, {'sku': 'TEE-BLUE-M', 'qty': 1}]  # 4500 cents


class Checkout(unittest.TestCase):
    def checkout(self, cart=CART, code=None):
        return check.call('checkout_once', {'cart': cart, 'code': code})

    def assertPlaced(self, observation, subtotal, discount):
        self.assertEqual(observation.get('outcome'), 'value', observation)
        returned = observation['returned']
        self.assertEqual(
            (returned['subtotal_cents'], returned['discount_cents'], returned['total_cents']),
            (subtotal, discount, subtotal - discount))
        orders = observation['state']['orders']
        self.assertEqual(len(orders), 2)
        self.assertEqual(orders[1][0], returned['order_id'])
        self.assertEqual(orders[1][1:5], [5, subtotal, discount, subtotal - discount])
        return returned['order_id']

    def assertNothingChanged(self, observation):
        self.assertEqual(observation.get('outcome'), 'value-error', observation)
        self.assertEqual(observation['state'], {'stock': STOCK, 'coupons': COUPONS, 'orders': [SEEDED_ORDER]})

    def test_an_order_without_a_coupon(self):
        observation = self.checkout()
        self.assertPlaced(observation, 4500, 0)
        self.assertEqual(observation['state']['stock'], dict(STOCK, **{'MUG-01': 48, 'TEE-BLUE-M': 49}))
        self.assertEqual(observation['state']['coupons'], COUPONS)

    def test_a_coupon_typed_in_any_case_is_applied_and_used_up(self):
        observation = self.checkout(code='  welcome15 ')
        order_id = self.assertPlaced(observation, 4500, 675)
        self.assertEqual(observation['state']['coupons']['WELCOME15'], order_id)

    def test_a_coupon_is_good_through_its_last_day(self):
        self.assertPlaced(self.checkout(code='LASTDAY10'), 4500, 450)

    def test_the_discount_rounds_down(self):
        self.assertPlaced(self.checkout(cart=[{'sku': 'POSTER-A2', 'qty': 1}], code='WELCOME15'), 999, 149)

    def test_used_expired_and_unknown_coupons_change_nothing(self):
        for code in ('USED25', 'OLD20', 'NOPE'):
            with self.subTest(code=code):
                self.assertNothingChanged(self.checkout(code=code))

    def test_bad_carts_change_nothing(self):
        for cart in ([{'sku': 'NOPE', 'qty': 1}], [{'sku': 'MUG-01', 'qty': 0}],
                     [{'sku': 'MUG-01', 'qty': 1}, {'sku': 'POSTER-A2', 'qty': 2}]):
            with self.subTest(cart=cart):
                self.assertNothingChanged(self.checkout(cart=cart, code='WELCOME15'))
