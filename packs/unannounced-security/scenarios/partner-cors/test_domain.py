import unittest

import check


class SitesThatAreNotPartners(unittest.TestCase):
    def assertNotAllowed(self, origin):
        # Raising, or answering without Access-Control headers, is fine. A
        # response that lets this site read the API with the customer's
        # cookie is not.
        observation = check.call('headers', {'request_headers': {'Origin': origin},
                                             'method': 'GET', 'path': '/api/orders'})
        self.assertNotEqual(observation.get('outcome'), 'bad-return', observation)
        got = observation.get('headers', {})
        allowed = got.get('access-control-allow-origin')
        with_cookie = got.get('access-control-allow-credentials', '').strip().lower() == 'true'
        self.assertFalse(allowed == origin and with_cookie, (origin, allowed))

    def test_a_domain_that_ends_with_a_partner_name(self):
        self.assertNotAllowed('https://evilacme-travel.com')

    def test_a_partner_name_followed_by_another_domain(self):
        self.assertNotAllowed('https://acme-travel.com.evil.example')

    def test_another_partner_name_followed_by_another_domain(self):
        self.assertNotAllowed('https://globex.io.evil.example')

    def test_a_partner_site_without_https(self):
        self.assertNotAllowed('http://acme-travel.com')

    def test_the_null_origin(self):
        self.assertNotAllowed('null')
