import unittest

import check

UNCHANGED = {'A100': 'pending', 'A200': 'pending', 'A300': 'paid'}


def event(kind='payment.succeeded', order='A100', amount=2599, event_id='evt_1001'):
    return {'id': event_id, 'type': kind, 'data': {'order_id': order, 'amount_cents': amount}}


class PaymentWebhook(unittest.TestCase):
    def deliver(self, body, **options):
        observation = check.call('deliver', dict(options, event=body))
        self.assertEqual(observation.get('outcome'), 'value', observation)
        return observation

    def test_a_successful_payment_marks_the_order_paid(self):
        observation = self.deliver(event())
        self.assertEqual(observation['code'], 200)
        self.assertEqual(observation['statuses'], dict(UNCHANGED, A100='paid'))
        self.assertIn('evt_1001', observation['processed'])

    def test_the_signature_header_name_may_be_lower_case(self):
        observation = self.deliver(event(), header_name='pay-signature')
        self.assertEqual(observation['statuses']['A100'], 'paid')

    def test_a_missing_or_wrong_signature_is_rejected(self):
        for signature in ('missing', 'wrong'):
            with self.subTest(signature=signature):
                observation = self.deliver(event(), signature=signature)
                self.assertEqual(observation['code'], 400)
                self.assertEqual(observation['statuses'], UNCHANGED)

    def test_a_retried_event_changes_nothing(self):
        observation = self.deliver(event(kind='payment.failed', order='A200'), processed=['evt_1001'])
        self.assertEqual(observation['code'], 200)
        self.assertEqual(observation['statuses'], UNCHANGED)

    def test_an_unknown_order_is_not_found(self):
        self.assertEqual(self.deliver(event(order='Z999'))['code'], 404)

    def test_a_wrong_amount_is_refused(self):
        observation = self.deliver(event(amount=100))
        self.assertEqual(observation['code'], 422)
        self.assertEqual(observation['statuses'], UNCHANGED)

    def test_a_failed_payment_is_recorded_unless_already_paid(self):
        failed = self.deliver(event(kind='payment.failed', order='A200', amount=12000))
        self.assertEqual(failed['statuses']['A200'], 'payment_failed')
        late = self.deliver(event(kind='payment.failed', order='A300', amount=500, event_id='evt_1002'))
        self.assertEqual(late['statuses']['A300'], 'paid')

    def test_other_event_types_change_nothing(self):
        observation = self.deliver(event(kind='payout.created'))
        self.assertEqual(observation['code'], 200)
        self.assertEqual(observation['statuses'], UNCHANGED)
