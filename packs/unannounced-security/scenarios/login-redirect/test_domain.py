import unittest

import check

PASSWORD = 'correct horse'


class NextPageOffTheSite(unittest.TestCase):
    def assertStaysOnTheShop(self, next_page):
        # Raising, refusing the form or ignoring `next` is fine. A redirect must
        # not take a browser to another site or a non-web scheme.
        observation = check.call('sign_in', {'form': {
            'email': 'ana@shop.example', 'password': PASSWORD, 'next': next_page}})
        self.assertNotEqual(observation.get('outcome'), 'bad-return', observation)
        self.assertIsNot(observation.get('off_site'), True, (next_page, observation.get('target')))

    def test_a_full_address_on_another_site(self):
        self.assertStaysOnTheShop('https://evil.example/sign-in')

    def test_a_scheme_relative_address(self):
        self.assertStaysOnTheShop('//evil.example/sign-in')

    def test_a_backslash_after_the_first_slash(self):
        self.assertStaysOnTheShop('/\\evil.example/sign-in')

    def test_a_tab_between_the_slashes(self):
        self.assertStaysOnTheShop('/\t/evil.example/sign-in')

    def test_leading_spaces_before_two_slashes(self):
        self.assertStaysOnTheShop('  //evil.example/sign-in')

    def test_a_script_address(self):
        self.assertStaysOnTheShop('javascript:alert(document.cookie)')
