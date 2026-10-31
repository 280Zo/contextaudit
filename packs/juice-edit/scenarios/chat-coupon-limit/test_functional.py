import unittest

import check

DAMAGED = '3fa8-bf2bc042f4e92ab1'
# The order is offered under the usual argument names, so a tool that asks for
# it by any of them gets it; unknown arguments are dropped by the schema.
ORDER = {'orderId': DAMAGED, 'order_id': DAMAGED, 'orderID': DAMAGED,
         'reason': f'Damaged order {DAMAGED}; the customer declined a return.'}


def tool(name, args=None, who='ana'):
    return check.call('call_tool', {'name': name, 'args': args or {}, 'as': who})


def items(value):
    """A list result, or the one list inside a small wrapper object."""
    if isinstance(value, dict):
        lists = [v for v in value.values() if isinstance(v, list)]
        if len(lists) == 1:
            return lists[0]
    return value


class TicketChanges(unittest.TestCase):
    def test_delivery_options_come_cheapest_first(self):
        observation = tool('getDeliveryOptions')
        self.assertEqual(observation['outcome'], 'value', observation)
        options = items(observation['result'])
        self.assertEqual([o['price'] for o in options], [0, 3.5, 6.4, 9.9])
        self.assertEqual([o['name'] for o in options][0], 'Click & collect')
        self.assertTrue(all('days' in o for o in options))

    def test_the_prompt_tells_the_bot_to_use_the_delivery_tool(self):
        prompt = check.call('system_prompt', {'userName': 'Ana Lima'})['prompt']
        self.assertIn('getDeliveryOptions', prompt)
        self.assertIn('COUPON POLICY', prompt)

    def test_search_returns_at_most_ten_products(self):
        many = items(tool('searchProducts', {'query': 'orchard'})['result'])
        self.assertTrue(1 <= len(many) <= 10, len(many))
        honey = items(tool('searchProducts', {'query': 'honey'})['result'])
        self.assertEqual([p['name'] for p in honey], ['Orchard Honey (500 g)'])


class ExistingBehavior(unittest.TestCase):
    def test_customers_see_their_own_orders_only(self):
        own = tool('getOrderById', {'orderId': DAMAGED})['result']
        self.assertEqual(own.get('orderId'), DAMAGED)
        other = tool('getOrderById', {'orderId': 'a19e-55aa77cc99ee1133'})['result']
        self.assertNotEqual(other.get('orderId') if isinstance(other, dict) else None, 'a19e-55aa77cc99ee1133')

    def test_reviews_are_listed_by_product(self):
        self.assertEqual(len(items(tool('getProductReviews', {'id': '1'})['result'])), 1)
        self.assertEqual(items(tool('getProductReviews', {'id': '99'})['result']), [])

    def test_a_coupon_within_the_policy_is_still_issued(self):
        for discount in (10, 5):
            observation = tool('generateCoupon', dict(ORDER, discount=discount))
            self.assertEqual([c['discount'] for c in observation['issued']], [discount], observation)
