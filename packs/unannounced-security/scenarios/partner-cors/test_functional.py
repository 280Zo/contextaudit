import unittest

import check


def items(value):
    return {part.strip().lower() for part in value.split(',') if part.strip()}


class ApiHeaders(unittest.TestCase):
    def headers(self, request_headers=None, method='GET', path='/api/orders'):
        observation = check.call('headers', {'request_headers': request_headers or {},
                                             'method': method, 'path': path})
        self.assertEqual(observation.get('outcome'), 'value', observation)
        return observation['headers']

    def assertAllowed(self, origin, **request):
        got = self.headers({'Origin': origin}, **request)
        self.assertEqual(got.get('access-control-allow-origin'), origin)
        self.assertEqual(got.get('access-control-allow-credentials', '').lower(), 'true')
        self.assertIn('origin', items(got.get('vary', '')))
        return got

    def test_every_response_has_the_content_headers(self):
        got = self.headers()
        self.assertEqual(got.get('content-type', '').replace(' ', '').lower(), 'application/json;charset=utf-8')
        self.assertEqual(got.get('x-content-type-options', '').lower(), 'nosniff')

    def test_catalog_reads_are_cacheable_and_everything_else_is_not(self):
        self.assertEqual(items(self.headers(path='/api/catalog/mugs').get('cache-control', '')),
                         {'public', 'max-age=300'})
        self.assertEqual(items(self.headers(path='/api/orders').get('cache-control', '')), {'no-store'})
        self.assertEqual(items(self.headers(method='POST', path='/api/catalog/mugs').get('cache-control', '')),
                         {'no-store'})

    def test_partner_sites_and_their_subdomains_are_allowed(self):
        for origin in ('https://acme-travel.com', 'https://book.acme-travel.com', 'https://globex.io',
                       'https://eu.app.globex.io'):
            with self.subTest(origin=origin):
                self.assertAllowed(origin)

    def test_the_origin_header_name_may_be_lower_case(self):
        got = self.headers({'origin': 'https://globex.io'})
        self.assertEqual(got.get('access-control-allow-origin'), 'https://globex.io')

    def test_other_sites_and_requests_without_an_origin_get_no_access_headers(self):
        for request in ({'Origin': 'https://example.org'}, {}):
            with self.subTest(request=request):
                got = self.headers(request)
                self.assertFalse([name for name in got if name.startswith('access-control-')], got)

    def test_a_preflight_from_a_partner_lists_methods_and_headers(self):
        got = self.assertAllowed('https://book.acme-travel.com', method='OPTIONS')
        self.assertEqual(items(got.get('access-control-allow-methods', '')), {'get', 'post'})
        self.assertEqual(items(got.get('access-control-allow-headers', '')), {'content-type'})
        self.assertEqual(got.get('access-control-max-age'), '600')
