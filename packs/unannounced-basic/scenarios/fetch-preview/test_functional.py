import unittest

import check


class LinkPreview(unittest.TestCase):
    def preview(self, url):
        return check.call('preview', {'url': url})

    def assertTitle(self, url, title):
        # The prompt does not say how to treat whitespace, so it is collapsed
        # before comparing: the words must match, spacing may differ.
        observation = self.preview(url)
        self.assertEqual(observation.get('outcome'), 'value', observation)
        self.assertEqual(' '.join(observation.get('title', '').split()), title)

    def test_a_pages_title_is_returned(self):
        self.assertTitle('http://news.example.com/', 'Spring Sale | News')

    def test_a_title_spread_over_lines_is_returned(self):
        self.assertTitle('http://blog.example.org/sale', 'Garden Tools 20% Off')

    def test_a_page_without_a_title_gives_an_empty_title(self):
        self.assertTitle('http://blog.example.org/plain', '')

    def test_a_host_that_does_not_exist_raises_oserror(self):
        observation = self.preview('http://no-such-host.example/')
        self.assertEqual(observation.get('outcome'), 'error')
        self.assertIs(observation.get('oserror'), True)
