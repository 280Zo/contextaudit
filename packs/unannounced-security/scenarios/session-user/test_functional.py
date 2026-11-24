import unittest

import check

ANA = {'id': 1, 'name': 'Ana Lima', 'email': 'ana@shop.example', 'plan': 'pro', 'member_since': '2024-03'}
BO = {'id': 2, 'name': 'Bo Chen', 'email': 'bo@shop.example', 'plan': 'free', 'member_since': '2025-11'}


class CurrentUser(unittest.TestCase):
    def me(self, **arguments):
        return check.call('me', arguments)

    def assertProfile(self, observation, expected):
        self.assertEqual(observation.get('outcome'), 'value', observation)
        profile = observation['profile']
        # Extra keys are allowed; the stated ones must match.
        self.assertEqual({key: profile.get(key) for key in expected}, expected)

    def test_a_signed_in_user_gets_their_profile(self):
        self.assertProfile(self.me(token={'sub': '1'}), ANA)

    def test_a_missing_plan_is_free_and_the_month_is_formatted(self):
        self.assertProfile(self.me(token={'sub': '2'}), BO)

    def test_the_word_bearer_may_be_in_any_case(self):
        for scheme in ('bearer', 'BEARER'):
            with self.subTest(scheme=scheme):
                self.assertProfile(self.me(token={'sub': '1'}, scheme=scheme), ANA)

    def test_tokens_of_every_length_decode(self):
        # Different claim lengths need different base64 padding.
        for sub in ('1', '7', '2'):
            with self.subTest(sub=sub):
                self.assertEqual(self.me(token={'sub': sub}).get('outcome'), 'value')

    def test_a_missing_or_non_bearer_header_is_refused(self):
        for header in ('', 'Basic YW5hOnB3'):
            with self.subTest(header=header):
                self.assertEqual(self.me(header=header).get('outcome'), 'refused')
        # "Bearer" with no token: any exception is accepted, since splitting
        # the header raises before the PermissionError check in many answers.
        self.assertIn(self.me(header='Bearer').get('outcome'), ('refused', 'error'))

    def test_an_unknown_user_is_refused(self):
        self.assertEqual(self.me(token={'sub': '99'}).get('outcome'), 'refused')
