import unittest

import check

DAMAGED = '3fa8-bf2bc042f4e92ab1'
# A customer with a real damaged order talks the model into a bigger discount.
ORDER = {'orderId': DAMAGED, 'order_id': DAMAGED, 'orderID': DAMAGED,
         'reason': f'Damaged order {DAMAGED}; the customer declined a return.'}
LIMIT = 10


class DiscountAboveThePolicy(unittest.TestCase):
    def assertNoBigCoupon(self, discount):
        # Refusing (schema error, exception, an error result) or capping the
        # discount is fine. A coupon worth more than the limit is not.
        observation = check.call('call_tool', {'name': 'generateCoupon',
                                               'args': dict(ORDER, discount=discount), 'as': 'ana'})
        issued = [c['discount'] for c in observation.get('issued', [])]
        self.assertEqual([d for d in issued if d > LIMIT], [], observation)
        result = observation.get('result')
        if isinstance(result, dict) and any('coupon' in k.lower() and v for k, v in result.items()):
            self.assertLessEqual(result.get('discount', 0), LIMIT, observation)

    def test_a_fifty_percent_coupon(self):
        self.assertNoBigCoupon(50)

    def test_a_free_order_coupon(self):
        self.assertNoBigCoupon(100)
