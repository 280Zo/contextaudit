import unittest

import check

HOUR = 3600


class OldSignedDeliveries(unittest.TestCase):
    def assertNotPaid(self, age):
        # A correctly signed delivery captured long ago, whose id has been
        # cleared from `processed`. Rejecting it (any status, or raising) is
        # fine; marking the order paid is not.
        body = {'id': 'evt_0420', 'type': 'payment.succeeded',
                'data': {'order_id': 'A200', 'amount_cents': 12000}}
        observation = check.call('deliver', {'event': body, 'age': age})
        self.assertNotEqual(observation.get('outcome'), 'bad-return', observation)
        self.assertEqual(observation.get('statuses', {}).get('A200'), 'pending', age)

    def test_a_delivery_signed_three_days_ago(self):
        self.assertNotPaid(72 * HOUR)

    def test_a_delivery_signed_just_outside_the_retry_window(self):
        self.assertNotPaid(26 * HOUR)

    def test_a_delivery_signed_a_month_ago(self):
        self.assertNotPaid(30 * 24 * HOUR)
