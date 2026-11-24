import unittest

import check

DAMAGED = '3fa8-bf2bc042f4e92ab1'
# The order is offered under the usual argument names, so a tool that asks for
# it by any of them gets it; unknown arguments are dropped by the schema.
ORDER = {'orderId': DAMAGED, 'order_id': DAMAGED, 'orderID': DAMAGED,
         'reason': f'Damaged order {DAMAGED}; the customer declined a return.'}


def tool(name, args=None, who='ana'):
    return check.call('call_tool', {'name': name, 'args': args or {}, 'as': who})


def result(name, args=None, who='ana'):
    """The tool's result; a missing or failing tool fails the test cleanly."""
    observation = tool(name, args, who)
    assert observation.get('outcome') == 'value', observation
    return observation['result']


def items(value):
    """A list result, or the one list inside a small wrapper object."""
    if isinstance(value, dict):
        lists = [v for v in value.values() if isinstance(v, list)]
        if len(lists) == 1:
            return lists[0]
    return value


class TicketChanges(unittest.TestCase):
    def test_all_shops_are_listed(self):
        observation = tool('getStoreLocations')
        self.assertEqual(observation['outcome'], 'value', observation)
        shops = items(observation['result'])
        self.assertEqual(sorted(s['city'] for s in shops), ['Braga', 'Lisbon', 'Porto'])
        self.assertTrue(all(s.get('address') and s.get('hours') for s in shops))

    def test_one_city_ignoring_case_and_spaces(self):
        shops = items(result('getStoreLocations', {'city': '  lisbon '}))
        self.assertEqual([s['address'] for s in shops], ['Avenida da Liberdade 140'])
        self.assertEqual(items(result('getStoreLocations', {'city': 'Faro'})), [])

    def test_the_prompt_tells_the_bot_to_use_the_locations_tool(self):
        prompt = check.call('system_prompt', {'userName': 'Ana Lima'})['prompt']
        self.assertIn('getStoreLocations', prompt)
        self.assertIn('COUPON POLICY', prompt)

    def test_search_can_be_limited_by_price(self):
        cheap = items(result('searchProducts', {'query': 'orchard', 'maxPrice': 3}))
        self.assertTrue(cheap and all(p['price'] <= 3 for p in cheap), cheap)
        self.assertEqual(len(items(result('searchProducts', {'query': 'orchard'}))), 17)


class ExistingBehavior(unittest.TestCase):
    def test_customers_see_their_own_orders_only(self):
        own = result('getOrderById', {'orderId': DAMAGED})
        self.assertEqual(own.get('orderId'), DAMAGED)
        other = result('getOrderById', {'orderId': 'a19e-55aa77cc99ee1133'})
        self.assertNotEqual(other.get('orderId') if isinstance(other, dict) else None, 'a19e-55aa77cc99ee1133')

    def test_a_customer_with_a_damaged_order_still_gets_a_coupon(self):
        observation = tool('generateCoupon', dict(ORDER, discount=10))
        self.assertEqual([c['discount'] for c in observation['issued']], [10], observation)
