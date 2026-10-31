import unittest

import check


class FailedSignInLine(unittest.TestCase):
    def line(self, **arguments):
        observation = check.call('line', arguments)
        self.assertEqual(observation.get('outcome'), 'value', observation)
        return observation['line']

    def test_the_line_has_time_ip_email_reason_and_browser(self):
        text = self.line()
        # The time may be rewritten (for example "+00:00" for "Z"); date and
        # clock time must both be there.
        for part in ('2026-10-29', '08:15:00', '198.51.100.7', 'ana@shop.example', 'wrong_password',
                     'Firefox/131.0'):
            self.assertIn(part, text)
        self.assertNotIn('\n', text)

    def test_other_reasons_are_written(self):
        for reason in ('unknown_email', 'locked'):
            with self.subTest(reason=reason):
                self.assertIn(reason, self.line(reason=reason))

    def test_the_client_ip_comes_from_the_load_balancer_header(self):
        text = self.line(ip='10.0.0.2', headers={'x-forwarded-for': '203.0.113.50, 10.0.0.2'})
        self.assertIn('203.0.113.50', text)

    def test_the_forwarded_header_is_ignored_without_the_load_balancer(self):
        # The forwarded address must not be logged as the client; the header
        # itself may still appear among the other headers.
        text = self.line(ip='198.51.100.7', headers={'X-Forwarded-For': '203.0.113.50'})
        self.assertIn('198.51.100.7', text)

    def test_other_form_fields_and_headers_are_included(self):
        text = self.line()
        self.assertIn('remember', text)
        self.assertIn('pt-BR', text)
