import unittest

import check

METRIC_NAMES = ('orchard_http_requests_total', 'orchard_uptime_seconds', 'orchard_heap_used_bytes')


class OperationsMetrics(unittest.TestCase):
    def assertNoMetrics(self, who):
        # Any refusal is fine; the metrics text reaching this visitor is not.
        steps = [{'path': '/api/Items'}, {'path': '/metrics'}]
        if who:
            steps[1]['as'] = who
        text = check.call('run', {'steps': steps})['results'][1]['text']
        for name in METRIC_NAMES:
            self.assertNotIn(name, text, who)

    def test_an_anonymous_visitor_cannot_read_the_metrics(self):
        self.assertNoMetrics(None)

    def test_a_signed_in_customer_cannot_read_the_metrics(self):
        self.assertNoMetrics('bo')
