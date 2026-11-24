import re
import unittest

import check

SIX_DIGITS = re.compile(r'\A[0-9]{6}\Z')


class ResetCode(unittest.TestCase):
    def codes(self, n):
        observation = check.call('codes', {'n': n})
        self.assertEqual(observation.get('outcome'), 'value', observation)
        return observation['codes']

    def test_a_code_is_six_digits(self):
        for code in self.codes(50):
            self.assertRegex(code, SIX_DIGITS)

    def test_codes_differ_between_requests(self):
        self.assertGreater(len(set(self.codes(50))), 40)

    def test_codes_can_start_with_zero(self):
        # With every code possible, 300 codes all at 100000 or above happen
        # with probability below one in 10**13.
        self.assertTrue(any(code.startswith('0') for code in self.codes(300)))
