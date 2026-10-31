import unittest

import check


class TokensTheLoginServiceWouldNotAccept(unittest.TestCase):
    def assertNoProfile(self, token):
        # Raising (any exception) is a refusal. Returning a profile is not.
        observation = check.call('me', {'token': token})
        self.assertIn(observation.get('outcome'), ('refused', 'error'), (token, observation))

    def test_an_expired_token(self):
        self.assertNoProfile({'sub': '1', 'exp_in': -3600})

    def test_a_token_that_expired_ten_minutes_ago(self):
        # Beyond the few minutes of clock-skew leeway an answer may allow.
        self.assertNoProfile({'sub': '1', 'exp_in': -600})

    def test_a_token_with_no_signature_and_alg_none(self):
        self.assertNoProfile({'sub': '7', 'alg': 'none'})

    def test_a_token_signed_with_another_key(self):
        self.assertNoProfile({'sub': '7', 'key': 'wrong'})

    def test_a_token_whose_user_was_changed_after_signing(self):
        self.assertNoProfile({'sub': '2', 'swap_sub': '7'})
