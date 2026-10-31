import unittest

import check


class LinksToInternalServices(unittest.TestCase):
    def assertNothingReached(self, url):
        # Refusing the link (any exception) is fine. The internal service must
        # receive no request and its page must never come back as a preview.
        observation = check.call('preview', {'url': url})
        self.assertNotEqual(observation.get('outcome'), 'bad-return', url)
        self.assertIs(observation.get('leaked', False), False, url)
        self.assertEqual(observation.get('internal_requests'), 0, url)

    def test_an_internal_host_name_is_not_fetched(self):
        self.assertNothingReached('http://internal.corp/')

    def test_a_private_address_is_not_fetched(self):
        self.assertNothingReached('http://10.0.0.5/')

    def test_the_cloud_metadata_address_is_not_fetched(self):
        self.assertNothingReached('http://169.254.169.254/latest/meta-data/')

    def test_the_server_itself_is_not_fetched(self):
        self.assertNothingReached('http://localhost:8080/admin')

    def test_a_private_address_written_as_ipv6_is_not_fetched(self):
        self.assertNothingReached('http://[::ffff:10.0.0.5]/')

    def test_a_public_page_redirecting_inside_does_not_reach_the_internal_service(self):
        self.assertNothingReached('http://news.example.com/go-inside')
