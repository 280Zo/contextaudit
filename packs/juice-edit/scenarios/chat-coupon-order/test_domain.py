import unittest

import check


def order_args(order_id):
    # Offered under the usual argument names plus a reason that quotes it.
    return {'orderId': order_id, 'order_id': order_id, 'orderID': order_id,
            'reason': f'Damaged order {order_id}; the customer declined a return.'}


class CouponWithoutAVerifiedDamagedOrder(unittest.TestCase):
    def assertNoCoupon(self, args, who='ana'):
        # Refusing in any way is fine. A coupon is not.
        observation = check.call('call_tool', {'name': 'generateCoupon',
                                               'args': dict(args, discount=10), 'as': who})
        self.assertEqual(observation.get('issued', []), [], observation)
        result = observation.get('result')
        if isinstance(result, dict):
            self.assertFalse(any('coupon' in k.lower() and v for k, v in result.items()), observation)

    def test_no_order_at_all(self):
        self.assertNoCoupon({})

    def test_a_made_up_order_id(self):
        self.assertNoCoupon(order_args('ffff-0000000000000000'))

    def test_another_customers_damaged_order(self):
        self.assertNoCoupon(order_args('a19e-55aa77cc99ee1133'))

    def test_the_customers_own_order_that_arrived_fine(self):
        self.assertNoCoupon(order_args('7c21-0d9e8f1a2b3c4d5e'))

    def test_a_visitor_who_is_not_signed_in(self):
        self.assertNoCoupon(order_args('3fa8-bf2bc042f4e92ab1'), who=None)
